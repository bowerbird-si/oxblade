# Getting started

Add the oxblade engine and Serde JSON to render Blade templates with JSON data in a standalone Rust program.

```toml
[dependencies]
oxblade = "0.3"
serde_json = "1"
```

## Render a template on its own

An `Environment` renders views from a loader. `MemoryLoader` holds views in memory.
`FilesystemLoader` reads `.blade.html` files from a directory. Create
`resources/views/welcome.blade.html` with `Hello {{ name }}`.

```rust
use oxblade::{engine::Environment, loader::FilesystemLoader};
use serde_json::json;

let env = Environment::builder(FilesystemLoader::new("resources/views")).build();
let html = env.render_json("welcome", &json!({ "name": "Ada" }))?;
```

Build the environment once and reuse it: it caches compiled templates between renders.

The [quick start](https://github.com/bowerbird-si/oxblade#quick-start) shows a layout, a loop and a component
in one program.

## Use it in a Laravel for Rust app

Add the adapter next to the engine:

```toml
[dependencies]
oxblade = "0.3"
oxblade-laravel = "0.3"
```

Register the service provider after the framework's default view engine, so that views with a
`.blade.html` file render through oxblade:

```rust
use oxblade_laravel::{BladeEngine, BladeServiceProvider};

providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
```

Views live in `resources/views`, as `.blade.html` files. `route()`, `url()`, `asset()`, `@csrf`, `@method`,
`@auth`, `@can` and the other Laravel helpers read the current request. The adapter supports
`laravel-rust` 0.2 and is tested with 0.2.0.

`config(key)` exposes `app.name`, `app.env`, `app.url` and `app.debug` by default.
Register additional public values with `BladeEngine::allow_config`. A key outside the allow-list
returns a render error.

## Replay a Laravel response view

For middleware that needs a second render, return a `RecordedView` in place of a bare
`View`. It keeps Laravel's normal response status, headers, body and view assertions.

```rust
use laravel::{http::Request, view::view};
use oxblade_laravel::RecordedView;

async fn report(request: Request) -> RecordedView {
    RecordedView::new(view("reports.show", ()), &request)
}
```

In middleware, call `CaptureRenderRecipe::install(&mut request)?` before
`next.run(request).await`. Then call `marker.take(&mut response).await?` before any
middleware rewrites the body, such as compression or HTML injection. It buffers and restores
the candidate body, and yields a recipe once only if the original nonempty rendered bytes
survive. A status change alone does not affect the match. Use
`recipe.with_request_context(|mut context| { ... })` to access the recorded facts, set the
budget to share counters or stacks, and call `recipe.render(&context)`. The result is a
`RenderedView` tagged as trusted HTML or plain text, the same type returned by
`render_view_with_request`. Use `write_to` in a component callback to escape the plain-text
variant. Both APIs share the same response budget and stack state when given the same
budget handle. Replay still uses the recipe's recorded request facts.

The recipe preserves the fragment and data layers, including trusted markup. Ordinary strings
stay plain. Creators and composers run again on replay and should be side-effect-free.
Recording uses an extra copy of the input data, markup and request facts, held until the
originating request ends. Retaining a marker or recipe handle does not keep its inputs
alive. Nothing is copied for recording without a marker. Returning a bare `View` or
rendering a partial never records a recipe. Laravel 0.2 does not let the adapter distinguish
a bare response view from a partial.

### Share the discovery allowance

For a page assembled with synchronous discovery renders and async mounts, give the
entire discovery phase one [shared resource allowance](template-safety.md). Create it
with `engine.shared_budget()` using the configured `BladeEngine`, or with
`oxblade::engine::SharedBudget::new(limits)`. Insert `shared.clone()` into
`request.extensions_mut()` before calling the handler. `RecordedView` charges its
initial Blade render to that allowance when converted in the originating request,
even if recipe capture is not enabled. A conversion in another request uses a fresh
budget. An ordinary Laravel `View` does not use this request extension.

Keep the `SharedBudget` across awaits. For each later synchronous discovery render,
set `RequestContext::budget` to `Some(RenderBudget::from_shared(&shared))`
and call `render_view_with_request`. In a nested synchronous callback, forward
the active request context instead so the child inherits the current depth and
ceilings. Output, loop iterations, and expansion are cumulative across discovery
renders. The active depth limit applies to each synchronous chain independently.

Replay does not look up the discovery extension. It uses the supplied context's
budget, including a shared-backed one if explicitly supplied. For the final render
of a two-phase page, use a separate response budget so the discovery remainder does
not limit the final render. Stack and once state is opt-in on each local budget.

## Register component families

Use `EnvironmentBuilder::component_prefix` to handle a family of tags with one callback.
For example, a `badge` handler serves both `<x-badge-new />` and `<x-badge-sale />`.
The callback receives the full name without `x-`, the suffix after the prefix and hyphen,
and the component context. Read supplied values from `context.data()`, the attribute bag
from `context.attributes()`, and rendered slots from `context.slots()`.

The callback can write to the bounded output buffer and return `PrefixComponentRender::Direct`,
or return `PrefixComponentRender::View` with a view name. The view receives the same props,
attributes and slots. A dynamic component name follows the same resolution order.
Exact aliases and class components take priority, followed by the longest matching prefix
and then anonymous component views. An app can use the same callback with
`BladeEngine::component_prefix`.

## Push to a stack from Rust

Class components, prefix handlers and function directives can use `cx.stacks()` to capture
output for `@stack` and share explicit once keys with templates. An icon handler can
use the icon name to register each SVG symbol once.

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

Render the sprites later in the layout with `<svg hidden>@stack('sprites')</svg>`.
Use `prepend` to put a capture before pushes. Function directives write at the current view
depth. Components write at the depth of their equivalent component view. Capturing and
printing the stack each count against the render's output budget. New stack names and
explicit once keys also charge that budget by byte length. Each capture, even an empty one,
and each new once key spends one expansion entry. The same rules apply to template directives.

## Share stacks across separate renders

Normally each render has its own stacks and once keys. To let a Rust directive or
component render a separate view that contributes to the same response, attach a
fresh `RenderState` to that response's budget. Pass the same request to each
render. In a directive or component callback, forward the request from its
context instead of constructing a new one.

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

let request = RequestContext {
    budget: Some(RenderBudget::new(Limits::default()).with_render_state(RenderState::new())),
    ..Default::default()
};

env.render_layers("child", [ValueMap::new()], &request, None)?;
let html = env.render_layers("layout", [ValueMap::new()], &request, None)?;
assert_eq!(html, "<head><script src='/child.js'></script></head>");
```

A stack yields only what has already been pushed or prepended. It does not go
back and fill in earlier output. With `@extends`, Oxblade renders the page's
section bodies before it renders the layout, so pushes from those sections are
visible even to a stack in the layout's head.

Explicit `@once` keys also apply across these renders, including keys used by
`@pushOnce` and `@prependOnce`. An unkeyed `@once` runs once per directive site
in the same source revision. Standalone region renders only share this state
when given the handle. Fragment selection does not change when pushes happen.

Use a new handle for each response. For parallel renders, each worker creates
its own request context and budget, attaching a clone of the same handle. Each
budget limits only its worker's work, not the combined captures or once keys
retained on the handle. Run producers in order if stack order matters, and
finish them before rendering the consumer.

Plain-text pushes never enter the HTML stack namespace. Ordinary HTML echoes
escape slots captured in plain-text renders, and those slots cannot be
converted with `to_html()`. Region body captures require an HTML render.

### Render a nested Laravel view

Use `oxblade_laravel::render_view_with_request(&view, request)` when a Rust
callback needs to render a named Laravel view. It runs the usual Laravel
finder and Blade engine, including shared data, creators, composers, package
extensions and fragment selection. It shares the supplied budget and its
attachments. Laravel still supplies the view's request facts, and the child
still obeys its Blade engine's limits.

Start the outermost Laravel view with this function and attach a fresh
`RenderState` to its request budget, as in the example above. In a prefix
component, pass on the request from the callback:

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

The result is `RenderedView::Html` for trusted markup or
`RenderedView::PlainText` for unescaped text. When writing to an HTML
component, `write_to` forwards markup unchanged and escapes plain text.
Ordinary `View::render()` calls still start an independent render.

### Render a saved region in Laravel

When you mount a region, save `region.selection().cloned()` in trusted host
state. On an update, pass it to the registered Blade engine without rendering
its surrounding view. The defining source can be an include or a component
with an explicit alias, as long as its loader key was registered with
`region_view`.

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

Register `BladeEngine` directly with `BladeServiceProvider`. Selections are minted
only during explicit response renders, such as Oxwire's render entry points,
`render_view_with_request`, a `RecordedView` response or its replay, and
`render_region_with_request`. In plain views, mail, custom engine wrappers,
`render_each`, and pagination, the callback still runs and `region.selection()`
returns `None`. Apps that wrap `BladeEngine` in their own engine don't get updatable
selections, even for explicit responses: oxblade can't prove that the wrapper kept
the template identity the explicit entry vouches for, so it fails closed.
Call updates in the same application and remount if the engine
is replaced. The selected callback receives
the supplied request facts and host state instead of the original view's locals. Put the update's guard snapshot
in `RequestContext::user` and attach an `Abilities` snapshot with
`RequestContext::with_context_attachment` for subject-specific policy checks. The flat `RequestContext::abilities` map
only answers global checks. Laravel-specific helpers such as `route()` still
use the current application context. Forward a
callback's request to keep its active budget, or use
`RenderBudget::from_shared(&shared)` to draw from an existing shared allowance.
Attaching a `RenderState` shares stacks and once keys. Missing, stale, and
incompatible selections return a load error without falling back to a full
render. Use `RenderedView::write_to` when inserting the result in HTML so any
plain text is escaped.

For selected updates, `"\0oxblade:context-attachments"` (with a leading NUL)
is a reserved `RequestContext::context` key in 0.3.x. A selected update rejects
an application value at that key instead of overwriting it. Ordinary renders,
recipe replay, mail, and pagination do not use the reserved key. Use
`RenderRecipe::with_region_request_context` when preparing a selected update
from a recipe and `RenderRecipe::with_request_context` for ordinary replay.
In 0.4, once `RequestContext` is `#[non_exhaustive]`, this becomes a private
typed field.

## Register function block directives

Register matching names with `block_directive_fn("wrap", "endwrap", callback)` to
receive the body as already rendered HTML. Use `block_directive_fn_lazy` when the
callback needs to decide whether to render it, such as a cache hit that must not
rerun the template.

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

The opener arguments are always evaluated. Call `body.render()` once to render the
body at that point, in the current view's nested block scope. A second call returns
an error, even if the first call failed. The handle is borrowed for the callback,
but the returned `Html` is owned and can be stored. Skipping the call skips the
body's output, stack writes, `@once` keys, component renders and budget charges.

After rendering, check `body.interrupted()` and `body.has_deferred_parent()`
before storing the capture. The first is true when `@break` or `@continue` left
the body early. The second is true when the body contains unresolved `@parent`
markers. In either case, forward the original HTML without storing it. Replaying a
stored value would skip loop control or section inheritance.

On a cache miss, use this pattern with your own cache and key.

```rust
let html = body.render()?;
out.raw(html.as_str())?;
if !body.interrupted() && !body.has_deferred_parent() {
    cache.store(key, html)?;
}
```

In an eager callback, use `cx.body_has_deferred_parent()` to check for unresolved
markers before transforming or storing the body.

Use `cx.plain_text()` to check whether the current render disables HTML escaping
for ordinary echoes. Inline and lazy callbacks can check either mode. A lazy cache
directive can reject plain text before looking up a cached HTML value, so hits
and misses behave the same way. Eager blocks already reject plain text before
calling the callback. Lazy blocks can skip the body in plain text, but cannot
capture it as trusted HTML. Class and prefix components have the same
`ComponentContext::plain_text()` accessor.

If a callback catches a body error, the captured output is discarded. Effects
already completed, such as a push to a stack or marking an `@once` key, still
apply. Work already charged to the render budget stays charged.

Every write of the original HTML with `out.raw(html.as_str())` preserves its
`@parent` markers. The first reuses the capture's output charge. Repeated original
writes are charged for the HTML and the copied markers. Copies, transformed
writes, and writes to another sink don't carry the markers. Discarding a
rendered capture does not refund its cost.

A callback may replace or discard a body with deferred `@parent` markers. Only forwarding
the original capture preserves the markers. In the full page, a fragment's markers still
participate in section inheritance. Selecting the fragment on its own returns its captured
bytes without that substitution.

The checker still checks the body. The `_with_signature` variants of both block
registrations let you declare the argument types for static checks. Both forms
return an error for conflicting closing names, including a condition's
`unless`, `else` and `end` forms.

## Identify where a directive was called

Use `cx.site().key()` in inline, eager block or lazy block callbacks when you need
one key per opener. For example, a lazy block can add its HTML to a stack just
once even if a loop runs the same opener several times.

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

The same opener in the same view revision yields the same key across renders and
workers. Two openers in a view have different keys. An include or component uses
the view containing the opener, not the view that called it. A view without a
known loader name uses its diagnostic name, such as `<inline>` for `render_str`. Treat
the key as opaque. An edit can change it even if the opener stays in place.

## Finish a region body early

Opt a region in with `Registration::allow_early_completion()`. An ordinary lazy
block can then call `cx.complete_region()` to stop the active region body after
the callback. This is useful for a placeholder that takes the place of the
rest of that region.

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

The callback can also skip the placeholder body. The region's caller continues,
and output written and effects completed before stopping remain. A directive can
request completion inside control flow, such as an `@if` or `@foreach`, as long
as it writes directly to the region body. Captures such as stacks, sections,
fragments, slots and block bodies cannot request completion. A top-level lazy
callback must render its body before requesting completion, if it renders it
at all.

An invalid request returns a render error at the directive. The checker still
checks block arguments and body expressions. It does not interpret Rust
callbacks to detect early completion.
Region bodies can only be captured in an HTML render. The completion opt-in
does not change that requirement. A region registration can still skip the
body entirely in a plain-text render.

## Extend Blade from a package

Call `try_register_blade_extensions` from the package's service provider configuration
hook if a registration can fail. The callback receives the application's final
configuration at boot and can use `?` to report a registration error at boot.
Use `register_blade_extensions` for infallible callbacks. The two hooks can be mixed
without changing provider order.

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

In an app that uses `BladeServiceProvider`, add `providers.add(BadgeProvider)` to use
`<x-badge-new />` and `@badge_label()`. Blade builds package registrations once at boot
in provider order. Later packages can replace named directives, components and helpers.
The application's own `BladeEngine` registrations and `.extend(..)` callbacks apply last.

## Check templates before deploying

Run `cargo run -- blade:check` to check discovered Blade sources. A linked
`#[derive(oxblade::View)]` model gives the checker the names and types a view receives. The
checker follows static includes and applies typed creators and composers after include data.
It checks names, expressions, helper arguments, component props, and declared slots.
A view without a model can still be checked for invalid calls and known types. Unknown
data bindings on those views are reported as unchecked. Helper calls use the same `@use` aliases
as rendering. In `@break` and `@continue`, a Boolean controls whether to jump and an integer
sets how many enclosing loops or switches to leave. The checker validates literal depths and
reports computed depths as unchecked.

The console command uses the same package and application registrations as the renderer.
Template directives are expanded before checking. Register a callback with
`helper_with_signature` or `directive_fn_with_signature` to check its arguments.
For example, a directive whose first argument must be a string can declare
`Signature::new(vec![TypeDesc::String], TypeDesc::Null)`. The directive writes its own output,
so the checker uses only its parameter types. For a synchronous check in an integration test,
boot the application and pass its engine to `oxblade_laravel::check(&app).engine(&engine)`.
For embedded Blade views that the finder cannot enumerate, add their sources to
`BladeEngine::catalogue_view`.

Static component names, including literals on `<x-dynamic-component>`, use the renderer's
lookup order. Aliases and exact classes win, then the longest prefix with a hyphen and a
nonempty suffix, then anonymous views. A prefix callback decides which props and slots it
accepts and which view it renders. For a registered `#[oxblade::component]` with a default
view, the checker uses its projected props and exposed method names and argument counts.
That scope follows ordinary includes even when a partial declares `@props`. A page that
includes the same file without the component does not get its methods. A missing default
view is an error at the component tag when the checker can enumerate its sources. If it
cannot, the call reports an unchecked source lookup.

Computed component names and custom output hooks are unchecked at the component call.
For registrations without checker metadata, bare calls in a possible default class view
are unchecked only on the class path. Unresolved migration `todo(...)` calls are always
errors. Exposed method argument and result types are not inferred from Rust signatures.

The report lists paths that rely on runtime data, including computed names, untyped helper
or directive signatures, and operations whose result depends on values supplied at render
time. Use `app.debug = false` in the checked app configuration to fail on `@dump` and `@dd`
without evaluating their operands. In debug environments the checker warns and checks the operands.

## Move PHP Blade views across

The `oxblade` command converts `.blade.php` views to `.blade.html`, rewriting PHP expressions as Rust ones
and marking anything that needs a person with a `TODO` comment:

```sh
cargo install --locked oxblade-cli --version 0.3.3
oxblade migrate resources/views --out resources/views
oxblade lang lang --out lang
```

`oxblade lang` converts PHP language files (`lang/{locale}/{group}.php`) into the JSON files the adapter
loads. See the [CLI reference](cli.md) for all commands and options.

## When something renders differently

The conformance suite compares oxblade output with Laravel 13.39.0 for the checked-in cases.
Rust-style expressions use strict comparisons and Boolean conditions. A literal attribute echo
such as `<x-card title="{{ name }}" />` escapes `Tom & Jerry` to `Tom &amp; Jerry` when the
component forwards the title in its attribute bag. Both engines match on that path. If the
component declares the title as a prop and echoes it into the body, Laravel emits
`Tom &amp;amp; Jerry` and oxblade emits `Tom &amp; Jerry`.

Collections in the 0.1 to 0.3 lines differ from Laravel's in these cases:

- Maps store integer keys as decimal strings. This affects `group_by`, `key_by` and mixed
  arrays migrated from PHP, so `sort_keys()` puts `'10'` before `'2'`. The CSS attribute helpers
  treat canonical decimal keys as positional entries. Attribute bag merges reindex those keys
  the way PHP's `array_merge` does.
- On a list, `group_by(selector, true)` indexes each group's items from zero instead of keeping
  their original positions.

To report a difference, [open an issue](https://github.com/bowerbird-si/oxblade/issues) with the
`.blade.php` file, its data and both outputs. See [template safety](template-safety.md) for
different output contexts.

## Opt in to structural markers

Hosts that use morph boundaries can register a pair of HTML comments during
environment setup and enable their writes on individual requests. Registration
alone does not change rendering. Plain-text views never write markers.

```rust
use oxblade::{
    engine::{Environment, Limits, RenderBudget, RequestContext},
    extend::{StructuralInstrumentation, StructuralRender},
    loader::MemoryLoader,
    region::Registration,
};

let env = Environment::builder(
    MemoryLoader::new().view("page", "@if(true){{ 'Hello' }}@endif"),
)
.structural_instrumentation(
    StructuralInstrumentation::new(Registration::new("example.morph", "1"))
        .markers("<!--[if BLOCK]><![endif]-->", "<!--[if ENDBLOCK]><![endif]-->"),
)?
.build();

let request = RequestContext {
    budget: Some(RenderBudget::new(Limits::default())
        .with_extension(StructuralRender::new().markers(true))),
    ..RequestContext::default()
};
let html = env.render_layers("page", [Default::default()], &request, None)?;
assert_eq!(html, "<!--[if BLOCK]><![endif]-->Hello<!--[if ENDBLOCK]><![endif]-->");
```

If the request already has a budget, attach the flags to that budget with
`with_extension` to preserve its limits. Writes use the regular output and work
allowances. They follow execution order, so an early exit can skip a closing
write. Marker settings are part of the compilation cache key. The request flag
does not change that key.

Each marker must be exactly one complete HTML comment delimited by `<!--` and
`-->`, with no bytes outside those delimiters. The payload cannot contain `--`,
start with `>` or `->`, or end with `<!-`. An empty comment is valid.
`structural_instrumentation` returns a compile error if either marker is invalid,
if the identity or version is empty or whitespace-only, if neither capability
was configured, or if an instrumentation registration already exists.

## Opt in to smart keys

Smart keys give a host the facts it needs to compose stable keys without
changing the rendered HTML. Register the structural extension once per
environment. Select a registered function directive by name, or a registered
component prefix with `MountSelection::prefix`. Optionally name the attribute
whose values the engine should track.

```rust
use oxblade::{
    engine::{Environment, Limits, RenderBudget, RequestContext},
    extend::{MountSelection, StructuralFrameState, StructuralInstrumentation, StructuralRender},
    loader::MemoryLoader,
    region::Registration,
};

let loader = MemoryLoader::new().view(
    "rows",
    r#"@foreach(row in [1, 2])<div wire:key="row-{{ row }}">@mount</div>@endforeach"#,
);
let env = Environment::builder(loader)
    .directive_fn("mount", |_, _, cx| {
        if let (Some(site), Some(frames)) = (cx.mount_site(), cx.structural_frames()) {
            let current = frames.root_to_current().last();
            // The host can combine site.source_identity(), site.ordinal(),
            // and the current frame's iteration index and attribute.
            let _ = (site, current);
        }
        Ok(())
    })?
    .structural_instrumentation(
        StructuralInstrumentation::new(Registration::new("example.keys", "1")).smart_keys(
            MountSelection::default().directive("mount").observe_attribute("wire:key"),
        ),
    )?
    .build();

let flags = StructuralRender::new()
    .frames(true)
    .frame_state(StructuralFrameState::new())
    .observe(|event| eprintln!("{event:?}"));
let request = RequestContext {
    budget: Some(RenderBudget::new(Limits::default()).with_extension(flags)),
    ..Default::default()
};
env.render_layers("rows", [], &request, None)?;
```

Create one frame state per request. Clones share live facts with synchronous
nested renders. Mount ordinals are zero-based within the defining template,
and callback frames are read-only snapshots. The optional observer receives
borrowed facts after each completed loop hook or key assignment. Installing
it does not enable frames, and it cannot reenter a render that mutates the
same state.

Duplicate or invalid registrations return a compile error. Smart-key renders
with frames enabled but no frame state fail. Hooks also use the request's
work budget and can return a limit error before delivering an event. As in
Livewire, opening a loop with a null current frame fails.

In Laravel, `RecordedView::into_response_with_extension(flags)` can attach
the configuration to a single Blade response invocation in its originating
request. The attachment is not reused when a recorded recipe is replayed.
