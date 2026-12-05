# Nested Laravel views with an explicit request

2026-12-05. GIN-3088.

A standalone adapter function takes a Laravel `View` and an Oxblade
`RequestContext`. The app's registered engine, not another engine instance
constructed by the caller, must render the view. Laravel owns template
construction, finder selection, shared data, fragment selection and request
facts. Reuse `View::render` so named children take the same path as ordinary
views, including the registered engine's creators, composers and package
extensions.

Laravel 0.2 does not take arguments for the selected engine. The adapter
passes the owned budget handle through a synchronous thread-local slot for the
named view. It takes the handle before configuring or running Blade, so ordinary
renders inside a callback cannot inherit it. No borrowed request data crosses
the slot. The scope restores the previous slot even on failure or panic.
A non-Blade render cannot return an explicit-request success.

Apply the engine's ceiling to a borrowed budget before handing it to the core
renderer or the adapter's own runtime work. The handle still shares counters,
active view depth and attachments with the parent, including the opt-in WP57
store. An ordinary render starts a fresh budget and local stack and once
state. It is up to the application to opt in to sharing at the response root.

Determine trust from the producer's configured render mode. Laravel requires
an HTML carrier from engines, so the explicit-request path returns plain text
out of band instead of wrapping it as trusted HTML. The result distinguishes
the two cases, and writing it to a direct HTML component escapes only text.

## Known limitation

The thread-local handoff is a workaround until Laravel for Rust offers a
view-engine hook for passing an explicit request. It matches by view name.
A different name cannot take the handoff. If a view creator or composer runs
before Blade's engine entry and renders the same view name first, that
reentrant render consumes the handoff. The intended render then starts its
own budget and does not share the parent's stacks or once keys. Blade's own
creators and composers run after engine entry, so they cannot intercept it.

The name check limits which view can take the handoff. It grants no HTML trust.
`RenderedView` keeps plain text distinct from trusted markup.
