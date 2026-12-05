# WP62 — Share a render allowance across synchronous renders

2026-12-05. Uses the existing runtime counters. The cache-only WP61 change
is a sequencing prerequisite, not part of this design.

## Scope

A host can discover a page and its children with synchronous renders separated by
asynchronous application work, then render the page once more with the response
budget. Discovery has **one** allowance, not one allowance per round, worker,
or child. If both phases use the response's configured limits, they can spend at
most twice those limits on metered output, iterations, and expansion.
This bounds the existing engine meters, not general evaluation work, async
mounts, compilation, arbitrary Rust callbacks, recipe snapshots, or elapsed time.

Add an opt-in, cloneable `engine::SharedBudget` with private counters and
immutable `Limits`. Construct it with `SharedBudget::new(limits)`.
The Laravel adapter should also offer `BladeEngine::shared_budget()` to seed a
fresh allowance with its configured response limits. Any tighter limits of the
actual rendering environment still apply. The shared handle is `Send + Sync`.
It can cross an await or be moved to another worker. A synchronous caller then
makes a `RenderBudget::from_shared(&shared)` and sets `RequestContext::budget`.
The budget, request context, and renderer remain thread-local.

## Counters and atomic ordering

Keep the local `Rc` counters and child-ceiling machinery. An optional
shared backing on that local counter set adds one atomic remaining counter
for each cumulative resource. Use `AtomicUsize` for output bytes, loop iterations,
and expansion entries. Cloning the shared handle clones the `Arc`, not the counters.
Do not add shared counters to `Limits` or change the unshared paths, error
messages, or existing charging sites.

Depth measures the active synchronous view chain, not work done over time.
Keep the configured depth limit in the shared handle but the active count in
the local budget. Layouts, includes, and explicitly inheriting callbacks share
the local count and its RAII guards. Simultaneous roots on separate workers do
not increase each other's depth. Keep the existing depth cap for built-in
traversal as well.

At each existing charging site:

1. Check the local remaining value and ceiling without changing them. Reject
   amounts greater than local remaining minus the local floor (saturating).
2. Atomically subtract the amount from the shared counter, if present, with
   a conditional compare-and-update loop using checked subtraction. Retry on
   contention. A rejected debit never underflows or changes either counter.
3. Commit the local debit only after the shared debit succeeds. Between the
   local check and commit there is no callback or yield, and no other thread
   can reach the local cells. There is no rollback window and no second
   shared charge when the local debit commits.

Use `Relaxed` for atomic loads, successful updates and failed compares. Each
counter's atomic modification order is enough to prevent lost updates and
underflow. The counters neither publish render data nor order different
resources. Remaining-output and remaining-expansion queries return the
minimum of the local amount and the shared load, as an advisory snapshot.
Another worker can spend it before the next charge. The debit always rechecks
atomically. In particular, do not implement a load followed by a store or an
unconditional subtraction.

Earlier successful charges are not refunded on render or callback failure.
A charge with a larger unit size can leave a remainder smaller than that unit.
Use one-unit charges to test exact exhaustion. An explicit budget must stay on
a metered path, including for literal-only output and optimized loops.

### Extension point for WP63

Keep the atomic backing private and centralize the local-check, shared-debit,
local-commit rule in the charge path. A future evaluation-work meter can add
its own immutable starting allowance and atomic remaining counter to that backing,
and a corresponding local counter, child ceiling and charge path. Extend
configuration additively without requiring a new field in existing `Limits`
literals or changing `SharedBudget::new(limits)`. WP62 adds no work counter,
work-limit configuration, or evaluation charging sites. It does not depend on
the withdrawn work-meter changes from WP61.

## Child ceilings and identity

Create the local counters from the configured limits, not from a snapshot of
the remaining atomic values. A tighter child ceiling is an upper bound on
what that child and its descendants can spend **from the same local lineage**
starting at the current local position. It is not a reservation or a floor
against the shared counters. Other workers can reduce what is globally
available, but they do not consume this child's local ceiling. Siblings
using the parent handle can still spend any remainder the parent can reach.

Constrain child handles by their inherited limits and the new environment's
limits, retaining the tighter inherited floors and depth cap. Keep the same
local counters and shared backing on clone, attachment, and constraint. The
shared handle offers no reset, widening API, or way to extract a fresh root
handle from a child.
Creating another local root from a host-owned shared handle opens a new
synchronous lineage, but never replenishes shared counters. Synchronous
nesting should forward the active budget, not create a new root. Trusted Rust
callers can deliberately start unrelated renders, just as before.

Keep WP58's weak local `BudgetIdentity` for forwarding already charged bodies.
An atomic pool is not a local identity. Two local roots using one shared
allowance are still distinct for forwarding credit and must charge a copy
across that boundary as today. A legitimate one-time forward within a local
lineage still does not debit again.

## Request inheritance, stacks and the recipe

WP57's `RenderState` is separate. A local budget may attach a clone of that
handle with `with_render_state`, or keep local stacks and once keys. The shared
allowance carries no request extensions, state, rendered data, or cache
identity. A host should use a separate stack and once store for the final
phase unless it intentionally wants to keep discovery side effects.

WP58's explicit-request inheritance carries the active, constrained local
budget and its attachments into callbacks. The adapter's
`render_view_with_request` uses that same handle and applies its own limits
before core rendering and adapter-side metered writes. A callback that chooses
the default request is not enrolled implicitly. [WP64](wp64.md) binds the
explicit Laravel handoff to the exact private view for that invocation, so
reentrant same-name renders cannot take the budget.

WP60's `RecordedView::new(view, &request)` also clones an optional
`SharedBudget` HTTP request extension. Pass it through the synchronous
exact-live-view handoff, alongside but independent of capture authority. It uses
the same invocation matcher as WP64. A different live view with the same name
cannot claim it. Use the same weak request-local identity as the recipe to constrain the handoff to the
originating request, even without a capture marker. A wrapper converted elsewhere
uses the ordinary fresh budget. The matching Blade engine entry consumes the
handoff once, constructs the local budget, and bounds it by both adapter and
environment limits. The adapter keeps that constrained handle through
finalization so an extension's tighter ceiling still covers mail output after
the core render.

Do not retain the allowance in a recipe or let unrelated ordinary renders claim
it. Whether an initial render can record a recipe does not decide whether it
spends the installed allowance. In particular, no capture marker or an unavailable
capture slot must not turn the initial render into discovery with a fresh allowance.
Preserve normal response conversion, capture eligibility, body binding, and
output trust. With no shared extension, the initial render is unchanged.

Later discovery roots make their own local budget from the same shared handle.
`RenderRecipe::render` never picks up the HTTP discovery extension. Replay
honors the budget in its explicit context, including a shared-backed budget
if the caller deliberately supplies one. Without a budget it uses the usual
fresh adapter budget. For two-phase rendering, give the final replay a
**separate response budget**, with its own attachments, so discovery cannot
spend the final allowance. The root renders once during `RecordedView` and
once on successful recipe replay. There is no extra root render to discover
it or copy its original inputs.

## Verification

Test each atomic counter with repeated and concurrent roots and exact
exhaustion. Exercise renders before and after a real suspension in a
`Send` future, with compile checks for `SharedBudget: Send + Sync` and for
the local budget remaining non-`Send`. Test tight children, descendants,
siblings, failing debits, independent root depths, and no lost updates.
Test that `RecordedView` spends discovery allowance before replay, later
discovery draws from the remainder, and only the independent final allowance
pays for the one replay. Test the no-extension path and that a matching
discovery root is still charged when recipe capture is unavailable.
