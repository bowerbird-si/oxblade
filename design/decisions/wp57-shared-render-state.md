# WP57 — Shared render state

2026-12-05.

A host sometimes needs to render a child independently, then let its parent yield
the child's stacks. Blade's view factory shares stacks and once keys across
nested view renders. Oxblade will let callers give a group of renders that same
scope explicitly. Nothing is shared by default.

## Ownership and ordering

`engine::RenderState` is a cloneable handle around an `Arc` with interior
mutability. It owns stack captures and once keys, not view data, sections, slots,
or fragment output. Attach it through `RenderBudget::with_render_state` on
`RequestContext::budget`. Read it through `RequestContext::render_state`. This uses
the existing typed attachment mechanism, like WP43's host request data, without
adding a field to the public request struct and breaking exhaustive literals.
Callbacks that pass their request on to a child automatically pass the handle
along. A renderer without the attachment still uses its existing local store.

The handle is `Send + Sync` even though each synchronous render, request context,
and budget remains thread-local. Async hosts can pass the handle to a task or
worker and construct the render inputs there. A mutex serializes each stack
write, lookup and once claim. No lock spans a body, callback, or evaluation.
Concurrent producers at the same depth are ordered by completed insertions,
with prepends yielded in reverse order. A competing once directive skips as
soon as another render claims its key, even if the winning body has not
finished. Callers must await all producers before rendering a consumer that
needs every contribution, and sequence producers if their ordering matters.

A stack yields only completed captures at the point it runs. It is not
backfilled and yielding does not consume it. Under `@extends` the renderer
finishes the child's nodes, including its section bodies, before it runs the
layout. No inheritance change is needed. Stack grouping follows the existing
Laravel depth order. Shared renders use the active response budget's view depth,
so a nested callback render using that request has the depth of a nested view.
Rendering a component view from a prefix-component handler with the same request
and its attached state is the supported way to compose components with the same
stack and once output as `@include`.
Independent budgets have independent depth counters. HTML and plain-text renders
use separate namespaces on the handle so a plain-text capture cannot become raw
HTML in another environment. A host-level render-each keeps its section and
fragment reset per row, but does not clear a caller-owned stack or once store.

### Capture trust follows the producer

Separate stack namespaces guard direct plain-text pushes, not values passed
to another renderer. Default and named slots keep the capture's trust mode.
A plain-text slot is still usable in a child template, but an ordinary HTML
echo escapes it, and `to_html()` rejects it. A plain-text region cannot
produce a `RenderedBody`: that API promises trusted HTML and can forward it
verbatim, so rejecting capture follows the WP43 phase 3a rule for function
blocks. An HTML region can still forward its charged, safely rendered body.

## Limits and failure

Use a fresh handle and one budget per response. Captures, new names, once claims
and every stack yield remain charged. Before cloning any stack buffer, the yield
charges for both the text and the in-memory byte size of its deferred `@parent`
offsets. The original directive still spends one output unit to create a marker.
A child inheriting a budget cannot reset the response counters or its view depth.
Its own tighter environment limits still apply. An ordinary callback forwarding
a request without a budget does not inherit the parent's counters. See
[WP58](wp58.md). The same state can be attached to different budgets when necessary,
for example on separate workers. In that case each budget only bounds its own work,
not the combined retained captures.

Like [WP43 phase 3a](wp43-phase3a.md), work is not transactional. A callback that
catches a body or child error discards the failed output, but completed pushes,
prepends, once claims and consumed budget remain. An unfinished stack capture is
not inserted. The once claim precedes the body and is not retried on failure.
Drop the request handle and its clones to discard the shared state.

## Identity, fragments and caches

Explicit once keys share one namespace with `@pushOnce`, `@prependOnce` and
`cx.stacks().once()`. Implicit keys in shared mode use the source's diagnostic name,
original and prepared text identity, and the directive's byte range in that
prepared source. A bounded digest represents the source identity without retaining
template text. Renderer-local file IDs are not comparable across separate
renders. The local store still uses spans as before.

A fragment selection still executes the usual template path and does not change
when stack side effects happen. Captured fragment text remains render-local.
An inline region uses the enclosing store. A standalone region starts with an
empty store unless its request supplies the handle. It can contribute to and
read the same stacks without sharing other region or view state.

This is runtime state, not part of a compilation key. WP54's exact-source
render program cache, the environment's compile cache, and the loader's shared
compile cache keep their keys and immutable programs. Reusing compiled code
does not reuse or skip render side effects. There is no stack snapshot or export API.
