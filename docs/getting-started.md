# Getting started

Install oxblade and render your first Blade template in standalone Rust or inside a Laravel for Rust application.

## Which crates to add

Oxblade splits into five crates at the same version so you depend only on what your application uses:

| Crate | Use it for |
| --- | --- |
| `oxblade` | Core template engine, loaders, expressions, components and static checker (no web framework required) |
| `oxblade-laravel` | `BladeServiceProvider`, `BladeEngine`, Laravel helpers (`route()`, `asset()`, `@csrf`, `@auth`, `@can`), pagination, `blade:check` and optional `mail` feature |
| `oxblade-macros` | Re-exported by `oxblade`: `#[derive(oxblade::View, oxblade::Shape, oxblade::Shared)]`, `#[oxblade::component]` and `#[oxblade::methods]` |
| `oxblade-mail` | Embedded Markdown email components, CommonMark rendering and CSS inlining (also wired through `oxblade-laravel`'s `mail` feature) |
| `oxblade-cli` | The `oxblade` command-line tool for migrating `.blade.php` views and PHP `lang/` files |

## Render a template on its own

Add `oxblade` and `serde_json`:

```toml
[dependencies]
oxblade = "0.6"
serde_json = "1"
```

An `Environment` renders views from a loader. `MemoryLoader` holds views in memory; `FilesystemLoader`
reads `.blade.html` files from a directory. Create `resources/views/welcome.blade.html`:

```blade
<h1>Hello, {{ name }}!</h1>
@if (unread > 0)
    <p>You have {{ unread }} unread messages.</p>
@endif
```

Build the environment once at startup and reuse it across renders so compiled templates stay cached in memory:

```rust
use oxblade::{engine::Environment, loader::FilesystemLoader};
use serde_json::json;

fn main() -> oxblade::error::Result<()> {
    let env = Environment::builder(FilesystemLoader::new("resources/views")).build();
    let html = env.render_json("welcome", &json!({ "name": "Reader", "unread": 3 }))?;
    println!("{html}");
    Ok(())
}
```

The [quick start](../crates/oxblade/examples/quickstart.rs) shows a layout, a loop and a component in
one runnable program.

Five Cargo features are enabled by default:

- `derive` — proc-macro re-exports (`#[derive(TemplateData)]`, `#[derive(Shape)]`, `#[derive(View)]`, `#[derive(Shared)]`, `#[oxblade::component]`, `#[oxblade::expose]`, `#[oxblade::methods]`).
- `format` — string, number, date/Carbon, and PHP migration helpers (`oxblade::formatting`, `Clock`, `EnvironmentBuilder::clock`).
- `markdown` — Markdown rendering (`str::markdown`, `str::inline_markdown`; implies `format`).
- `check` — static template checker (`oxblade::check`, `Environment::configure_checker`, `Environment::register_method_types`; in `oxblade-laravel`, `BladeCheck`, `CheckResult`, `check()`, and `blade:check`).
- `structural` — Livewire-style structural marker and smart-key instrumentation (`EnvironmentBuilder::structural_instrumentation`, `StructuralInstrumentation`).

If a standalone app only needs the core template renderer (layouts, components, slots, loops, escaping, translations, collections, and `@json`/`@js`), disable defaults to cut clean compile time and release binary size:

```toml
[dependencies]
oxblade = { version = "0.6", default-features = false, features = ["derive"] }
```

Without `format` or `markdown`, formatting helpers (`str::*`, `number::*`, `date`/`now`, `php::*`, and Markdown helpers) are unavailable to both the renderer and the checker. A dependency that enables oxblade's default features can still bring them in.

## Use it in a Laravel for Rust app

Add `oxblade-laravel` next to `oxblade` (it forwards the same five default features — `markdown`, `format`, `check`, `derive`, and `structural` — so downstream crates can opt out with `default-features = false`; enabling `mail` also enables `markdown`):

```toml
[dependencies]
oxblade = "0.6"
oxblade-laravel = "0.6"
```

Register `BladeServiceProvider` after the framework's default view engine so `.blade.html` views in
`resources/views` render through oxblade:

```rust
use oxblade_laravel::{BladeEngine, BladeServiceProvider};

providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
```

From there, templates can call `route()`, `url()`, `asset()`, `config()`, `__()`, `trans_choice()`,
`@csrf`, `@method`, `@error`, `old()`, `@auth` and `@can` against the active request. `oxblade-laravel`
supports `laravel-rust` 0.3 and is tested with 0.3.0.

`config(key)` exposes only `app.name`, `app.env`, `app.url` and `app.debug` by default. Register
additional public keys with `BladeEngine::allow_config`; any key outside the allow-list returns a render
error. See [Forms, auth and Laravel](forms-and-laravel.md) for route registration, forms and policies,
and [`examples/laravel-app`](../examples/laravel-app/README.md) for a complete tested application.

## Add syntax inside echoes

Register an echo source transform to accept syntax the expression parser does not know, such as
`{{ name | upper }}`. The callback receives the source of each escaped echo before the expression is
parsed and returns the expression to parse instead. A package registers it like any other Blade
extension, and `blade:check` checks the rewritten echo the way it renders.

```rust
use oxblade::{engine::Environment, loader::MemoryLoader, region::Registration};

let views = MemoryLoader::new().view("page", "Hello, {{ GREETING }}!");
let env = Environment::builder(views)
    .echo_source(Registration::new("example.greeting", "1"), |source| {
        Ok(source.trim().eq("GREETING").then(|| "'ADA'".to_owned()))
    })
    .build();

assert_eq!(env.render("page", Default::default())?, "Hello, ADA!");
```

Return `None` to leave an echo as it is; its positions stay exact. The registration takes a
package-qualified ID and a version, and a shared loader cache keeps programs apart by it, so change
the version when the transform's output changes. The same registration is required to reuse a bound
region selection or re-mint it from a descriptor. Raw echoes, legacy echoes and `@{{ … }}` are not
transformed. All replacements in one template compilation, including intermediate results when
transforms are chained, count toward an 8 MiB limit.

## Check templates before deploying

Run `cargo run -- blade:check` to validate every discovered `.blade.html` view against your
`#[derive(oxblade::View)]` models, component props, slots and helper signatures in CI. See
[Typed views and checking](typed-views.md) for the full checker reference.

## Move PHP Blade views across

The `oxblade` command converts `.blade.php` views to `.blade.html`, rewriting PHP expressions as Rust ones
and marking anything that needs a person with a `TODO` comment:

```sh
cargo install --locked oxblade-cli --version 0.6.6
oxblade migrate resources/views --out resources/views
oxblade lang lang --out lang
```

`oxblade lang` converts PHP language files (`lang/{locale}/{group}.php`) into the JSON files the adapter
loads. See [Migrating from PHP](migrating-from-php.md) for a worked walkthrough and the
[CLI reference](cli.md) for all commands and options.

## When something renders differently

The conformance suite checks both engines' output against the checked-in cases for Laravel 13.39.0.
Rust-style expressions use strict comparisons and Boolean conditions. A literal attribute echo
such as `<x-card title="{{ name }}" />` escapes `Salt & Pepper` to `Salt &amp; Pepper` when the
component forwards the title in its attribute bag. Both engines match on that path. If the
component declares the title as a prop and echoes it into the body, Laravel emits
`Salt &amp;amp; Pepper` and oxblade emits `Salt &amp; Pepper`.

Collections in the 0.1 to 0.6 lines differ from Laravel's in these cases:

- Maps store integer keys as decimal strings. This affects `group_by`, `key_by` and mixed
  arrays migrated from PHP, so `sort_keys()` puts `'10'` before `'2'`. The CSS attribute helpers
  treat canonical decimal keys as positional entries. Attribute bag merges reindex those keys
  the way PHP's `array_merge` does.
- On a list, `group_by(selector, true)` indexes each group's items from zero instead of keeping
  their original positions.

### Deliberate deviations

- An escaped echo or a raw echo of trusted HTML immediately after `@endverbatim` renders normally.
  Laravel 13.39.0 prints its internal raw-block placeholder and the echo source instead.
  With a space before an escaped echo, both engines render it.
- Literal `--parent--holder--` in a section or a `@yield` fallback stays literal, including
  when sections are shared across renders. Laravel 13.39.0 converts its internal escape
  placeholder to `@parent`.
- A directive spelling inside a quoted `{{ … }}` echo (such as `{{ "z @endif" }}`) stays literal.
  Laravel's statement pass scans raw template text before echoes are parsed, rewriting the
  spelling inside the string literal into compiled PHP source (for example `<?php endif; ?>`,
  which `{{ … }}` then HTML-escapes into the output). Oxblade lexes echoes and directives in a
  single pass that respects echo boundaries and string literals, and has no PHP codegen
  representation for built-in or custom Rust directives.

To report a difference, [open an issue](https://github.com/bowerbird-si/oxblade/issues) with the
`.blade.php` file, its data and both outputs. See [Template safety](template-safety.md) for
different output contexts and [Troubleshooting](troubleshooting.md) for common errors.

## Opt in to structural markers

Markers are opt-in. Register native comments on the Blade environment and
return `RecordedView` from the route. Put `StructuralRender::new().markers(true)` in the HTTP request extensions
before wrapping the view.

```rust
use oxblade::{extend::{StructuralInstrumentation, StructuralRender}, region::Registration};
use oxblade_laravel::{BladeEngine, RecordedView, view};

let engine = BladeEngine::new().extend(|builder| {
    builder.structural_instrumentation(
        StructuralInstrumentation::new(Registration::new("example.morph", "1"))
            .markers("<!--[if BLOCK]><![endif]-->", "<!--[if ENDBLOCK]><![endif]-->"),
    ).expect("valid marker registration")
});
// Register the engine through BladeServiceProvider. Inside the handler:
request.extensions_mut().insert(StructuralRender::new().markers(true));
let response = RecordedView::new(view("page", ()), &request);
```

- Use `render_region_response_with_request` to return a terminal selected-region
  HTTP response. Put the optional flags on its `RequestContext` budget.
- Use `render_region_with_request` to inspect or splice a selected-region value.
  It never emits markers.

Plain `View::render()`, plain `View::into_response()`, and ordinary value
render APIs never emit markers, even with flags attached. Sections, pushes,
slots, fragments and ordinary directive captures still see stock bytes.

For separately rendered components, use `render_view_marked_with_request`
and forward the returned `MarkedHtml` through `DirectiveOutput::write_marked`
or the direct component writer's `Output::write_marked`. From a region callback, use `Region::render_body_marked` to do the same for
the island body. Use `render_region_marked_with_request` to obtain a typed
selected update for further assembly. A markers-off render or a capture
writes only the clean HTML, even if the child has sites.

Use `MarkedResponse` to assemble transport wrappers around marked pieces
when there is no enclosing template writer. Use `MarkedHtml::with_html_inserted`
to insert trusted attributes at a clean byte boundary and keep site
positions aligned with the new markup. The assembler can forward the assembled
result as another `MarkedHtml` or finalize it into HTTP body bytes. The
carrier's `.html()` is always the markers-off HTML. Freezing or serializing
keeps only that HTML. To forward sites, splice the carrier itself instead of
writing its string.

Markers are charged to the regular output and work budgets. Openers and
closers are independently eligible, so an early exit or native lexical
boundary can leave a lone marker. Registration belongs to the compilation
cache key. Request flags do not change that key.

Oxblade preserves the markers-off compile result and callback order. Livewire's
marker precompiler can change which directive tokens Blade compiles, including
whether a spelling is escaped or executable. Those templates are outside the
marker byte-parity guarantee. If oxblade rejects a template with markers off,
enabling markers still returns the compile error without executing callbacks or
producing output. See the [WP66 implementation boundaries](https://github.com/bowerbird-si/oxblade/blob/main/design/decisions/wp66-structural-instrumentation.md#pr-1-implementation-boundaries).

Each marker must be exactly one complete HTML comment delimited by `<!--` and
`-->`, with no bytes outside those delimiters. The payload cannot contain `--`,
start with `>` or `->`, or end with `<!-`. An empty comment is valid.
`structural_instrumentation` returns a compile error if either marker is invalid,
if the identity or version is empty or whitespace-only, if neither capability
was configured, or if an instrumentation registration already exists.

## Next

- [Templates and expressions](templates-and-expressions.md): echoes, control flow, loops, expressions and helpers.
- [Layouts, stacks and components](layouts-and-components.md): inheritance, stacks, anonymous and class components.
- [Cookbook](cookbook.md): complete recipes for forms, pagination, mail, components, custom directives and policies.
- [Extending oxblade](extending.md): custom directives, component prefixes, replay recipes, shared budgets and regions.
## Opt in to smart keys

Smart keys give a host the facts it needs to compose stable keys without
writing key assignments into the HTML. Register the structural extension once per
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
let request = RequestContext::default()
    .with_budget(RenderBudget::new(Limits::default()).with_extension(flags));
let prepared = env.__adapter_prepare_response("rows", [], &request, None)?;
let body = oxblade::engine::__adapter_finalize_response(prepared);
let _bytes = body.into_response_bytes();
```

Create one frame state per request. Clones share live facts with synchronous
response renders. Ordinary value APIs and capture bodies do not execute key hooks. Mount ordinals are zero-based within the defining template,
and callback frames are read-only snapshots. The optional observer receives
borrowed facts after each completed loop hook or key assignment. Installing
it does not enable frames, and it cannot reenter a render that mutates the
same state. Frame-enabled responses also follow Livewire's loop boundaries
when repeated spellings move an opener or closer. Frames-off responses keep
the stock template's execution and bytes.

Duplicate or invalid registrations return a compile error. Smart-key renders
with frames enabled but no frame state fail. Hooks also use the request's
work budget and can return a limit error before delivering an event. As in
Livewire, opening a loop with a null current frame fails.

In Laravel, `RecordedView::into_response_with_extension(flags)` can attach
the configuration to a single Blade response invocation in its originating
request. The attachment is not reused when a recorded recipe is replayed.
