# Extending oxblade

Register custom directives, conditions, helpers, formatters, component prefixes and region hooks in oxblade.

Both standalone `EnvironmentBuilder` and `BladeEngine` can be extended with Rust callbacks. In a Laravel for Rust app, reach core builder methods such as `directive*`, `condition`, `helper_with_signature`, `stringable`, `component` and `work_limit` through `BladeEngine::extend`, or register them from a package's service provider with `try_register_blade_extensions`.

## Inline directives, conditions and helpers

Registration methods that can conflict with existing directive or closing names return `oxblade::error::Result<Self>`.

### Template and function directives

Use `directive(name, template)` for a simple inline template expansion with positional placeholders (`{0}`, `{1}`) and an optional `{args}`, or `directive_fn(name, callback)` when you need evaluated arguments and direct access to the output sink:

```rust
use oxblade::{engine::Environment, loader::MemoryLoader};

let env = Environment::builder(MemoryLoader::new())
    .directive("copyright", "&copy; {{ {0} }}")?
    .directive_fn("money", |args, out, _| {
        let cents = args.integer(0)?;
        out.escaped(&format!("{}.{:02}", cents / 100, (cents % 100).abs()))
    })?
    .build();

let html = env.render_str("@copyright(2026) · @money(1995)", Default::default())?;
assert_eq!(html, "&copy; 2026 · 19.95");
```

Use `directive_fn_with_signature` to declare argument types for `blade:check` (see [Typed views and checking](typed-views.md#extensions-and-signatures)).

### Custom conditional blocks

`condition(name, predicate)` creates `@name(...)`, `@elsename(...)`, `@unlessname(...)` and `@endname` in one step. Plain `@else` also works inside the block. Directive names run to the end of the identifier, so separate the branch body from `@else` with markup or whitespace (`@elseDisabled` would be read as one unknown directive):

```rust
use oxblade::{engine::Environment, loader::MemoryLoader};

let env = Environment::builder(MemoryLoader::new())
    .condition("feature", |name: &str| name == "billing")?
    .build();

let html = env.render_str(
    "@feature('billing')<b>Enabled</b>@else<i>Disabled</i>@endfeature",
    Default::default(),
)?;
assert_eq!(html, "<b>Enabled</b>");
```

### Helpers, stringables and aliases

- **`helper(name, closure)` / `helper_with_signature(name, closure, signature)`:** expose a Rust function to expressions as `name(...)`. In Laravel, `BladeEngine::helper` registers untyped helpers directly; use `BladeEngine::extend` for `helper_with_signature`.
- **`stringable(name, formatter)`:** register a named formatter used by `#[shape(display = "name")]` and custom value display.
- **`tag_namespace(namespace, prefix)`:** map colon tags onto the hyphenated component family, so `tag_namespace("ui", "widgets")?` makes `<ui:button />` render the same component as `<x-widgets-button />` (a `widgets` prefix handler, a class component or an anonymous view). It returns `Result<Self>`. For Blade's double-colon form `<x-ui::button />`, register the namespace instead with `component_namespace("ui", [...])` for class components or `anonymous_component_namespace(directory, "ui")` for anonymous views.
- **`alias_component(view, alias)` and `alias_include(view, alias)`:** map shorter component tags or `@alias(...)` include directives onto existing view names (`alias_include` returns `Result<Self>`).

## Register component families

Use `EnvironmentBuilder::component_prefix` to handle a family of tags with one callback. For example, a `badge` handler serves both `<x-badge-new />` and `<x-badge-sale />`. The callback receives the full name without `x-`, the suffix after the prefix and hyphen, and the component context. Read supplied values from `context.data()`, the attribute bag from `context.attributes()`, and rendered slots from `context.slots()`.

The callback can write to the bounded output buffer and return `PrefixComponentRender::Direct`, or return `PrefixComponentRender::View` with a view name. The view receives the same props, attributes and slots. A dynamic component name follows the same resolution order. Exact aliases and class components take priority, followed by the longest matching prefix and then anonymous component views. An app can use the same callback with `BladeEngine::component_prefix`.

## Push to a stack from Rust

Class components, prefix handlers and function directives can use `cx.stacks()` to capture output for `@stack` and share explicit once keys with templates. An icon handler can use the icon name to register each SVG symbol once:

```rust
let stacks = cx.stacks();
stacks.once(&format!("icon:{name}"), || {
    stacks.push("sprites", |capture| {
        capture.raw("<symbol id=\"")?;
        capture.escaped(name)?;
        capture.raw("\"><path d=\"M1 1h8v8H1z\" /></symbol>")
    })
})?;
```

Render the sprites later in the layout with `<svg hidden>@stack('sprites')</svg>`. Use `prepend` to put a capture before pushes. Function directives write at the current view depth. Components write at the depth of their equivalent component view. Capturing and printing the stack each count against the render's output budget. New stack names and explicit once keys also charge that budget by byte length. Each capture, even an empty one, and each new once key spends one expansion entry. The same rules apply to template directives.

## Share stacks across separate renders

Normally each render has its own stacks and once keys. To let a Rust directive or component render a separate view that contributes to the same response, attach a fresh `RenderState` to that response's budget. Pass the same request to each render. In a directive or component callback, forward the request from its context instead of constructing a new one:

```rust
use oxblade::{
    engine::{Environment, Limits, RenderBudget, RenderState, RequestContext},
    loader::MemoryLoader,
    value::ValueMap,
};

let env = Environment::builder(MemoryLoader::new()
    .view("child", "@push('scripts')<script src='/child.js'></script>@endpush")
    .view("layout", "<head>@stack('scripts')</head>"))
    .build();

let request = RequestContext::default()
    .with_budget(RenderBudget::new(Limits::default()).with_render_state(RenderState::new()));

env.render_layers("child", [ValueMap::new()], &request, None)?;
let html = env.render_layers("layout", [ValueMap::new()], &request, None)?;
assert_eq!(html, "<head><script src='/child.js'></script></head>");
```

A stack yields only what has already been pushed or prepended. It does not go back and fill in earlier output. With `@extends`, Oxblade renders the page's section bodies before it renders the layout, so pushes from those sections are visible even to a stack in the layout's head.

Use `RenderState::with_shared_sections()` in place of `RenderState::new()` if the same renders
should also share completed `@section` captures. A later `@yield` sees what has been captured
so far, including sections defined by an independently rendered child. A layout's own section
can fill the child's `@parent`, as it would within one render. The handle still shares stacks and
once keys, but not fragments. HTML and plain-text captures stay separate. Use a fresh handle per
response and run captures in order if the result depends on that order.

Explicit `@once` keys also apply across these renders, including keys used by `@pushOnce` and `@prependOnce`. An unkeyed `@once` runs once per directive site in the same source revision. Standalone region renders only share this state when given the handle. Fragment selection does not change when pushes happen.

Use a new handle for each response. For parallel renders, each worker creates its own request context and budget, attaching a clone of the same handle. Each budget limits only its worker's work, not the combined captures or once keys retained on the handle. Run producers in order if stack order matters, and finish them before rendering the consumer.

Plain-text pushes never enter the HTML stack namespace. Ordinary HTML echoes escape slots captured in plain-text renders, and those slots cannot be converted with `to_html()`. Region body captures require an HTML render.

### Render a nested Laravel view

Use `oxblade_laravel::render_view_with_request(&view, request)` when a Rust callback needs to render a named Laravel view. It runs the usual Laravel finder and Blade engine, including shared data, creators, composers, package extensions and fragment selection. It shares the supplied budget and its attachments. Laravel still supplies the view's request facts, and the child still obeys its Blade engine's limits.

Start the outermost Laravel view with this function and attach a fresh `RenderState` to its request budget, as in the example above. In a prefix component, pass on the request from the callback:

```rust
use laravel::view::view;
use oxblade::{error::{Error, ErrorKind}, extend::PrefixComponentRender};
use oxblade_laravel::{BladeEngine, render_view_with_request};

let engine = BladeEngine::new().component_prefix("widget", |_, _, cx, out| {
    let child = view("widgets.summary", ());
    render_view_with_request(&child, cx.request())
        .map_err(|error| Error::new(ErrorKind::Render, error.to_string(), None))?
        .write_to(out)?;
    Ok(PrefixComponentRender::Direct)
});
```

The result is `RenderedView::Html` for trusted markup or `RenderedView::PlainText` for unescaped text. When writing to an HTML component, `write_to` forwards markup unchanged and escapes plain text. Ordinary `View::render()` calls still start an independent render.

## Record a response view for middleware replay

If middleware needs to re-render a response view with a fresh budget or shared stack state, return `RecordedView::new(view, &request)` from the handler instead of a bare `View`. `RecordedView` keeps Laravel's normal response status, headers, body and view assertions:

```rust
use laravel::{http::Request, view::view};
use oxblade_laravel::RecordedView;

async fn report(request: Request) -> RecordedView {
    RecordedView::new(view("reports.show", ()), &request)
}
```

In middleware, call `CaptureRenderRecipe::install(&mut request)?` before `next.run(request).await`. Then call `marker.take(&mut response).await?` before any middleware rewrites the body, such as compression or HTML injection. It buffers and restores the candidate body, and yields a recipe once only if the original nonempty rendered bytes survive. A status change alone does not affect the match. Use `recipe.with_request_context(|mut context| { ... })` to access the recorded facts, set the budget to share counters or stacks, and call `recipe.render(&context)`. The result is a `RenderedView` tagged as trusted HTML or plain text, the same type returned by `render_view_with_request`. Use `write_to` in a component callback to escape the plain-text variant. Both APIs share the same response budget and stack state when given the same budget handle. Replay still uses the recipe's recorded request facts.

The recipe preserves the fragment and data layers, including trusted markup. Ordinary strings stay plain. Creators and composers run again on replay and should be side-effect-free. Recording uses an extra copy of the input data, markup and request facts, held until the originating request ends. Retaining a marker or recipe handle does not keep its inputs alive. Nothing is copied for recording without a marker. Returning a bare `View` or rendering a partial never records a recipe. Laravel 0.5 does not let the adapter distinguish a bare response view from a partial.

### Share the discovery allowance

For a page assembled with synchronous discovery renders and async mounts, give the entire discovery phase one [shared resource allowance](template-safety.md). Create it with `engine.shared_budget()` using the configured `BladeEngine`, or with `oxblade::engine::SharedBudget::new(limits)`. Insert `shared.clone()` into `request.extensions_mut()` before calling the handler. `RecordedView` charges its initial Blade render to that allowance when converted in the originating request, even if recipe capture is not enabled. A conversion in another request uses a fresh budget. An ordinary Laravel `View` does not use this request extension.

Keep the `SharedBudget` across awaits. For each later synchronous discovery render, set `RequestContext::budget` to `Some(RenderBudget::from_shared(&shared))` and call `render_view_with_request`. In a nested synchronous callback, forward the active request context instead so the child inherits the current depth and ceilings. Output, loop iterations and expansion are cumulative across discovery renders. The active depth limit applies to each synchronous chain independently.

Replay does not look up the discovery extension. It uses the supplied context's budget, including a shared-backed one if explicitly supplied. For the final render of a two-phase page, use a separate response budget so the discovery remainder does not limit the final render. Stack and once state is opt-in on each local budget.

## Register function block directives

Register matching names with `block_directive_fn("wrap", "endwrap", callback)` to receive the body as already rendered HTML. Use `block_directive_fn_lazy` when the callback needs to decide whether to render it, such as a cache hit that must not rerun the template:

```rust
use oxblade::{engine::Environment, extend::Body, loader::MemoryLoader};

let blade = Environment::builder(MemoryLoader::new())
    .block_directive_fn_lazy("show_when", "endshow_when", |args, body: Body, out, _| {
        if args.string(0)? == "yes" {
            let html = body.render()?;
            out.raw(html.as_str())?;
        }
        Ok(())
    })?
    .build();

let html = blade.render_str(
    "@show_when('no'){{ not_evaluated() }}@endshow_when",
    Default::default(),
)?;
assert!(html.is_empty());
```

The opener arguments are always evaluated. Call `body.render()` once to render the body at that point, in the current view's nested block scope. A second call returns an error, even if the first call failed. The handle is borrowed for the callback, but the returned `Html` is owned and can be stored. Skipping the call skips the body's output, stack writes, `@once` keys, component renders and budget charges.

After rendering, check `body.interrupted()` and `body.has_deferred_parent()` before storing the capture. The first is true when `@break` or `@continue` left the body early. The second is true when the body contains unresolved `@parent` markers. In either case, forward the original HTML without storing it. Replaying a stored value would skip loop control or section inheritance.

On a cache miss, use this pattern with your own cache and key:

```rust
let html = body.render()?;
out.raw(html.as_str())?;
if !body.interrupted() && !body.has_deferred_parent() {
    cache.store(key, html)?;
}
```

In an eager callback, use `cx.body_has_deferred_parent()` to check for unresolved markers before transforming or storing the body.

Use `cx.plain_text()` to check whether the current render disables HTML escaping for ordinary echoes. Inline and lazy callbacks can check either mode. A lazy cache directive can reject plain text before looking up a cached HTML value, so hits and misses behave the same way. Eager blocks already reject plain text before calling the callback. Lazy blocks can skip the body in plain text, but cannot capture it as trusted HTML. Class and prefix components have the same `ComponentContext::plain_text()` accessor.

If a callback catches a body error, the captured output is discarded. Effects already completed, such as a push to a stack or marking an `@once` key, still apply. Work already charged to the render budget stays charged.

Every write of the original HTML with `out.raw(html.as_str())` preserves its `@parent` markers. The first reuses the capture's output charge. Repeated original writes are charged for the HTML and the copied markers. Copies, transformed writes and writes to another sink don't carry the markers. Discarding a rendered capture does not refund its cost.

A callback may replace or discard a body with deferred `@parent` markers. Only forwarding the original capture preserves the markers. In the full page, a fragment's markers still participate in section inheritance. Selecting the fragment on its own returns its captured bytes without that substitution.

The checker still checks the body. The `_with_signature` variants of both block registrations let you declare the argument types for static checks. Both forms return an error for conflicting closing names, including a condition's `unless`, `else` and `end` forms.

### Identify where a directive was called

Use `cx.site().key()` in inline, eager block or lazy block callbacks when you need one key per opener. For example, a lazy block can add its HTML to a stack just once even if a loop runs the same opener several times:

```rust
use oxblade::{engine::Environment, loader::MemoryLoader};

let blade = Environment::builder(MemoryLoader::new())
    .block_directive_fn_lazy("sidebar_asset", "endsidebar_asset", |_, body, _, cx| {
        let site = cx.site();
        cx.stacks().once(site.key(), || {
            let html = body.render()?;
            cx.stacks().push("sidebar-assets", |capture| capture.raw(html.as_str()))
        })
    })?
    .build();
```

The same opener in the same view revision yields the same key across renders and workers. Two openers in a view have different keys. An include or component uses the view containing the opener, not the view that called it. A view without a known loader name uses its diagnostic name, such as `<inline>` for `render_str`. Treat the key as opaque. An edit can change it even if the opener stays in place.

## Regions and partial updates

Regions (`EnvironmentBuilder::region_fn` and `BladeEngine::region_fn`) let a host framework intercept a named block directive, inspect its arguments, capture or replace its body and optionally re-render just that region later.

### Finish a region body early

Opt a region in with `Registration::allow_early_completion()`. An ordinary lazy block can then call `cx.complete_region()` to stop the active region body after the callback. This is useful for a placeholder that takes the place of the rest of that region:

```rust
use oxblade::{engine::Environment, loader::MemoryLoader, region::Registration};

let blade = Environment::builder(MemoryLoader::new())
    .region_fn(
        "panel", "endpanel",
        Registration::new("example.panel", "1").allow_early_completion(),
        |region| {
            let capture = region.render_body_plain(Default::default())?;
            region.out().write_body(capture)
        },
    )?
    .block_directive_fn_lazy("placeholder", "endplaceholder", |_, body, out, cx| {
        let html = body.render()?;
        out.raw(html.as_str())?;
        cx.complete_region()
    })?
    .build();

let html = blade.render_str(
    "@panel()@placeholder()<loading/>@endplaceholder\n<expensive/>@endpanel",
    Default::default(),
)?;
assert_eq!(html, "<loading/>");
```

The callback can also skip the placeholder body. The region's caller continues, and output written and effects completed before stopping remain. A directive can request completion inside control flow, such as an `@if` or `@foreach`, as long as it writes directly to the region body. Captures such as stacks, sections, fragments, slots and block bodies cannot request completion. A top-level lazy callback must render its body before requesting completion, if it renders it at all.

An invalid request returns a render error at the directive. The checker still checks block arguments and body expressions. It does not interpret Rust callbacks to detect early completion. Region bodies can only be captured in an HTML render. The completion opt-in does not change that requirement. A region registration can still skip the body entirely in a plain-text render.

### Render a saved region in Laravel

`render_region_with_request` and `Region::bound_selection` are available since 0.3.4. When you mount a region in an explicit response, save `region.bound_selection().cloned()` in trusted host state. On an update, pass the bound selection to the registered Blade engine without rendering its surrounding view. The defining source can be an include or a component with an explicit alias, as long as its loader key was registered with `region_view`.

```rust
use oxblade::{engine::RequestContext, region::{RegionSelection, RegionState}};
use oxblade_laravel::{RenderedView, render_region_with_request};

fn update(
    selection: &RegionSelection,
    state: &RegionState,
    request: &RequestContext<'_>,
) -> laravel::Result<RenderedView> {
    render_region_with_request(selection, state, request)
}
```

Register `BladeEngine` directly with `BladeServiceProvider`. `region.bound_selection()` returns `Some` for trusted catalogue sources only during explicit response renders through the directly registered engine—Oxwire's render entry points, `render_view_with_request`, `RecordedView` and its replay, and `render_region_with_request`. Oxwire and other islands integrations should save this selector at mount time. `region.bound_selection()` returns `None` in ordinary views, mail, custom engine wrappers, `render_each`, and pagination, even when those renders run inside an explicit response: apps that wrap `BladeEngine` in their own engine still run the callback, but oxblade can't prove that the wrapper kept the template identity the explicit entry vouches for, so it fails closed.

`region.selection()` keeps its v0.3.3 behavior on every path, explicit responses included. It returns an unbound selector for trusted catalogue sources that an equivalent unbound core environment can reopen, while `render_region_with_request` rejects it with a load error. `EnvironmentBuilder::bind_region_selections()` applies only to standalone core environments; the Laravel adapter controls binding itself, so that setting does not enable bound selections in ordinary adapter renders.

Call updates with a selection bound to the current application. Remount or re-mint if the engine is replaced. The selected callback receives the supplied request facts and host state instead of the original view's locals. Put the update's guard snapshot in `RequestContext::user` and attach an `Abilities` snapshot with `RequestContext::with_context_attachment` for subject-specific policy checks. The flat `RequestContext::abilities` map only answers global checks. Laravel-specific helpers such as `route()` still use the current application context. Forward a callback's request to keep its active budget, or use `RenderBudget::from_shared(&shared)` to draw from an existing shared allowance. Attaching a `RenderState` shares stacks and once keys. Missing, stale, and incompatible selections return a load error without falling back to a full render. Use `RenderedView::write_to` when inserting the result in HTML so any plain text is escaped.

#### Re-mint a selection after a restart

Use `region.bound_selection().and_then(RegionSelection::descriptor)` at mount time if an update may reach a different worker. The descriptor is a capability to enter the named region. Keep it in server-side state tied to the authenticated mount, or encode it with `to_bytes()` and authenticate those bytes as part of a signed snapshot. Call `SelectionDescriptor::from_trusted_bytes()` only after reading trusted storage or verifying the whole snapshot and its mount association. The format’s checksum detects corruption, not forgery. The decoder rejects records larger than 16 KiB. Do not pass an unauthenticated request parameter to the decoder.

```rust
use oxblade::{engine::RequestContext, region::{RegionState, SelectionDescriptor}};
use oxblade_laravel::{RenderedView, remint_region_selection, render_region_with_request};

fn update_after_restart(
    descriptor: &SelectionDescriptor,
    state: &RegionState,
    request: &RequestContext<'_>,
) -> laravel::Result<RenderedView> {
    let selection = remint_region_selection(descriptor)?;
    render_region_with_request(&selection, state, request)
}
```

Call `oxblade_laravel::warm()` at boot to make re-minting available before the worker’s first ordinary Blade render. In Laravel 0.5, use the application’s `booted` callback, after `BladeServiceProvider` has registered and booted the engine.

```rust
let app = laravel::Application::configure()
    // Register BladeServiceProvider with the rest of the application’s providers.
    .booted(|_| async {
        if let Err(error) = oxblade_laravel::warm() {
            eprintln!("Blade warm-up failed: {error}");
        }
    })
    .create();
```

Warm-up does not inherit request-shared data or the session, and is a no-op once the finder is available. If it fails or you skip it, re-minting fails closed until an ordinary Blade render gives the adapter the application’s finder. Log warm-up failures rather than failing boot if your application can continue without early re-minting. It checks the current trusted catalogue, defining source (including its resolved name and prepared revision), compile configuration and exact region. It does not evaluate expressions, run region callbacks or render the caller. If the selection is stale, remount. To share the cost of re-minting with the update or an enclosing render, pass its budget to `remint_region_selection_with_budget`. Re-minting does not reconstruct the mount's data or replace the host's authorization checks. With Laravel 0.5, compile-only validation of trusted views embedded in the binary charges their bytes immediately after one UTF-8 validation. Filesystem reads are bounded before reading. See [Preflight before running actions](cookbook.md#preflight-before-running-actions) for live selections and action ordering.

For selected updates, `RequestContext::with_context_attachment` and `RequestContext::context_attachment` store host-only typed data in a private field on `RequestContext`, completely separate from `RequestContext::context` (so application context keys never collide). Use `RequestContext::clone_host_state` when building a fresh `RequestContext` with validated or compacted request maps while preserving `budget`, `environment`, `locale`, and private context attachments. Use `RenderRecipe::with_region_request_context` when preparing a selected update from a recipe and `RenderRecipe::with_request_context` for ordinary replay.

## Template closure directives

Register a block directive whose body compiles into a callable value bound in the enclosing view with `EnvironmentBuilder::closure_directive`. Companion packages use this hook to provide inline template partials (`@capture(name, arg = default) ... @endcapture`) without inventing custom syntax outside the compiler and static checker.

Implement a header parser returning `oxblade::closures::ClosureHeader` (the target variable name, byte offsets within the opener text, and ordered `ClosureParameter` entries with optional default-expression byte ranges) and a `ClosureStyle` (controlling any literal `lead`, `trail`, or `at_site` text; `ClosureStyle::default()` emits none):

```rust
use oxblade::{
    closures::{ClosureHeader, ClosureHeaderError, ClosureParameter, ClosureStyle},
    engine::Environment,
    loader::MemoryLoader,
    region::Registration,
};
use serde_json::json;

fn parse_capture(args: &str) -> Result<ClosureHeader, ClosureHeaderError> {
    let base = args.as_ptr() as usize;
    let mut parts = args.split(',').filter(|s| !s.trim().is_empty());
    let first = parts.next().ok_or_else(|| ClosureHeaderError {
        message: "expected a capture name".into(),
        offset: 0,
    })?;
    let target = first.trim();
    let target_offset = target.as_ptr() as usize - base;

    let mut parameters = Vec::new();
    for part in parts {
        if let Some((name, default)) = part.split_once('=') {
            let name = name.trim();
            let default = default.trim();
            let start = default.as_ptr() as usize - base;
            parameters.push(ClosureParameter {
                name: name.to_owned(),
                offset: name.as_ptr() as usize - base,
                default: Some(start..start + default.len()),
            });
        } else {
            let name = part.trim();
            parameters.push(ClosureParameter {
                name: name.to_owned(),
                offset: name.as_ptr() as usize - base,
                default: None,
            });
        }
    }
    Ok(ClosureHeader {
        target: target.to_owned(),
        target_offset,
        parameters,
    })
}

let env = Environment::builder(MemoryLoader::new().view(
    "page",
    "@capture(greet, who, prefix = 'Hello')<b>{{ prefix }}, {{ who }}!</b>@endcapture\n\
     {{ greet(name) }} / {{ greet(name, 'Hi') }}",
))
.closure_directive(
    "capture",
    "endcapture",
    Registration::new("app.capture", "1"),
    ClosureStyle::default(),
    parse_capture,
)?
.build();

let html = env.render_json("page", &json!({ "name": "Ada" }))?;
assert_eq!(html, "<b>Hello, Ada!</b> / <b>Hi, Ada!</b>");
```

Captured closures snapshot view bindings by value, enforce minimum required arity (matching PHP closures by ignoring extra arguments, and reporting missing required arguments statically in `blade:check`), respect view depth and `RenderBudget` limits, preserve structural markers in marked renders, and reject cross-render smuggling if a closure escapes its originating render.

## Structural markers, slots and attribute-bag methods

Frameworks that morph HTML fragments need deferred structural comments (for example Livewire's block markers) without letting markers leak into plain renders, JSON serialization, or string operations.

- **Instrumenting templates:** call `EnvironmentBuilder::structural_instrumentation(StructuralInstrumentation::new(reg).markers(open, close))` and opt a request into marker recording with `budget.with_extension(StructuralRender::new().markers(true))`.
- **Forwarding marked HTML:** pass a `MarkedHtml` carrier into a template via `Value::marked_html(marked)` (or splice it directly into `DirectiveOutput::write_marked(marked)`, a direct prefix component's `output.write_marked(marked)`, or a `MarkedResponse::write_marked(marked)`). `MarkedHtml::html()`, `freeze()`, and `serde::Serialize` always expose only clean HTML without markers, even during a marked render. Region bodies rendered with `Region::render_body_marked` and lazy block bodies rendered with `Body::render_marked` also preserve deferred `@parent` section-inheritance positions when forwarded through `DirectiveOutput::write_marked` (while other sinks such as `MarkedResponse`, `Value::marked_html`, and `to_bytes` ignore them).
- **Reading slots in direct prefix callbacks:** inside `component_prefix(...)`, call `context.slots().names()` to iterate all captured slot names (`"slot"` and named slots), `context.slots().named_names()` to iterate only explicitly authored `<x-slot>` / `@slot` names, `context.slots().marked(name)` to take a budgeted `Option<MarkedHtml>` carrier, and `context.slots().default_marked()` / `context.slots().default_text()` to read the implicit default body independently of an authored slot named `"slot"` (marked accessors return an error in plain-text renders, while `text`/`default_text` always return clean text). Register with `component_prefix_with_options(prefix, PrefixComponentOptions::new().preserve_slots(true).preserve_closing_newline(true), handler)` when a custom tag prefix needs authored slot names, untrimmed slot bytes, preserved marker boundaries immediately after `</x-slot>`, or preserved line endings after paired closing tags.
- **Detached lazy block captures:** inside `block_directive_fn_lazy(...)`, call `body.render_marked()` to obtain a single-use `MarkedHtml` carrier that can be finalized into a detached `MarkedResponse` (for example script or asset effects) or forwarded into `out.write_marked(...)`.
- **Persisting marked carriers across requests:** encode a `MarkedHtml` carrier with `to_bytes()` (version-1 format `OXMH\x01` with deduplicated marker table and 32-byte BLAKE3 checksum) and restore it on a later request with `MarkedHtml::from_trusted_bytes(bytes, &budget)`. Treat the bytes as trusted markup and capability metadata — authenticate them inside a signed snapshot before decoding; the 16 MiB cap and `RenderBudget` work/output meters apply on restore.
- **Custom attribute-bag methods:** register package methods on `oxblade::attributes::AttributeBag` (for example `attributes.wire(...)`) with `EnvironmentBuilder::attribute_bag_method(AttributeBagMethod::new(...))`.
- **Context-aware precompilers and opener metadata:** register `EnvironmentBuilder::precompiler_with_context` (or `precompiler_with_context_and_registration` for cacheable transforms) to receive `oxblade::extend::PrecompilerContext`, which exposes the finalized `tag_namespaces()` map regardless of registration order. Inside class components and `component_prefix` handlers, `ComponentContext::opener()` returns `Option<ComponentOpener>` (including `opener.namespace()` for custom tag namespaces such as `<livewire:counter />`) and `ComponentContext::forwarded_keys()` returns `ForwardedKeys` (`Recorded(&BTreeSet<String>)` or `Unavailable`) for exact spread-attribute provenance.
- **Custom `blade:check` package hooks:** register `EnvironmentBuilder::template_check` (or `BladeEngine::template_check` / `BladeCheck::template_check`) to inspect visited templates via `TemplateCheckContext` and `HtmlAttribute` without exposing `oxblade::ast` (see [Typed views and checking](typed-views.md#package-template-check-hooks-templatecheck)).
- **Passing extra typed/marked values from Laravel:** `oxblade_laravel` provides `render_view_with_request_and_values`, `render_view_marked_with_request_and_values`, `render_region_with_request_and_values`, `render_region_marked_with_request_and_values`, and `render_region_response_with_request_and_values` so callbacks can supply non-JSON `Value` entries such as `Value::marked_html(...)` alongside request facts. Single-fragment views created with `view(...).fragment("panel")` work on `render_view_marked_with_request` and `render_view_marked_with_request_and_values`, keeping deferred marker sites inside the selected `@fragment`.

See the [Cookbook](cookbook.md#forward-marked-slots-and-persist-lazy-slots-across-requests) for a tested end-to-end mount and lazy-resume example.

## Extend Blade from a package

Call `try_register_blade_extensions` from a package's service provider configuration hook if a registration can fail. The callback receives the application's final configuration at boot and can use `?` to report a registration error at boot. Use `register_blade_extensions` for infallible callbacks. The two hooks can be mixed without changing provider order:

```rust
use laravel::{config::{Config, Env}, foundation::ServiceProvider};
use oxblade::extend::PrefixComponentRender;
use oxblade_laravel::try_register_blade_extensions;

pub struct BadgeProvider;

impl ServiceProvider for BadgeProvider {
    fn config(&self, config: &mut Config, _: &Env) {
        try_register_blade_extensions(config, |blade, _| {
            blade
                .component_prefix("badge", |_, suffix, _, out| {
                    out.raw("<strong>")?;
                    out.escaped(suffix)?;
                    out.raw("</strong>")?;
                    Ok(PrefixComponentRender::Direct)
                })
                .directive("badge_label", "Badges")
        });
    }
}
```

In an app that uses `BladeServiceProvider`, add `providers.add(BadgeProvider)` to use `<x-badge-new />` and `@badge_label()`. Blade builds package registrations once at boot in provider order. Later packages can replace named directives, components and helpers. The application's own `BladeEngine` registrations and `.extend(..)` callbacks apply last.

## Next steps

- See custom directives, class components and prefix handlers tested end to end in the [Cookbook](cookbook.md).
- Read [Performance and caching](performance.md) for render limits and `SharedBudget` tuning.
- Review security boundaries for custom hooks in [Template safety](template-safety.md).
