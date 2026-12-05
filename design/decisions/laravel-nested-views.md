# Nested Laravel views with an explicit request

2026-12-05. GIN-3088.

A standalone adapter function takes a Laravel `View` and an Oxblade
`RequestContext`. The app's registered engine, not another engine instance
constructed by the caller, must render the view. Laravel owns template
construction, finder selection, shared data, fragment selection and request
facts. Reuse `View::render` so named children take the same path as ordinary
views, including the registered engine's creators, composers and package
extensions.

Laravel 0.2 does not take arguments for the selected engine. The adapter checks the
view data depth, then renders a private clone for each explicit invocation. A scoped
thread-local slot matches only the innermost invocation's clone by its live name
buffer address, which Laravel borrows when creating the engine template. Reentrant
renders of the original view do not match. Blade takes the budget before configuring
or rendering, so ordinary renders inside a callback cannot inherit it. No borrowed
request data crosses the slot. The scope restores the previous slot even on failure
or panic.

Apply the engine's ceiling to a borrowed budget before handing it to the core
renderer or the adapter's own runtime work. The handle still shares counters,
active view depth and attachments with the parent, including the opt-in WP57
store. An ordinary render starts a fresh budget and local stack and once
state. It is up to the application to opt in to sharing at the response root.

Determine trust from the producer's configured render mode. Laravel requires
an HTML carrier from engines, so the exact Blade invocation stages its successful
bytes and their trust tag out of band. Blade returns a unique invocation carrier.
The helper rejects a missing Blade result or a carrier that the registered engine
did not forward unchanged. Writing the result to a direct HTML component escapes
only text. See [WP64](wp64.md).
