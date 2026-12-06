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
oxblade = "0.3"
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

Markdown helpers are enabled by default. If a standalone app does not use them, set
`oxblade = { version = "0.3", default-features = false }` to omit the Markdown parser.
Without the `markdown` feature, `str::markdown`, `str::inline_markdown` and their string methods
are unavailable to both the renderer and the checker. A dependency that enables oxblade's default
features can still bring them in.

## Use it in a Laravel for Rust app

Add `oxblade-laravel` next to `oxblade`:

```toml
[dependencies]
oxblade = "0.3"
oxblade-laravel = "0.3"
```

Register `BladeServiceProvider` after the framework's default view engine so `.blade.html` views in
`resources/views` render through oxblade:

```rust
use oxblade_laravel::{BladeEngine, BladeServiceProvider};

providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
```

From there, templates can call `route()`, `url()`, `asset()`, `config()`, `__()`, `trans_choice()`,
`@csrf`, `@method`, `@error`, `old()`, `@auth` and `@can` against the active request. `oxblade-laravel`
supports `laravel-rust` 0.2 and is tested with 0.2.0.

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
cargo install --locked oxblade-cli --version 0.3.5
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

Collections in the 0.1 to 0.3 lines differ from Laravel's in these cases:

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

To report a difference, [open an issue](https://github.com/bowerbird-si/oxblade/issues) with the
`.blade.php` file, its data and both outputs. See [Template safety](template-safety.md) for
different output contexts and [Troubleshooting](troubleshooting.md) for common errors.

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
write. Opener and closer eligibility are independent, so a lone closing marker
can also appear. Marker settings are part of the compilation cache key. The
request flag does not change that key.

Until capture span tables land in the next release, oxblade omits markers
inside sections, pushes and stacks, component slots, fragments and
render-to-string captures. Template checks and string reads see the same
content as when markers are off. This includes a callback that calls a
separate renderer with its supplied request, even if the outer environment
did not register markers. If the callback forwards a clone of the request's
`StructuralRender` flags to another thread, the clone still suppresses markers.
Includes rendered directly into the response can still emit markers.
Livewire falls back to its normal morphing behaviour where these hints are absent.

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
if the identity or version is empty or whitespace-only, if no marker capability
was configured, or if an instrumentation registration already exists.

## Next

- [Templates and expressions](templates-and-expressions.md): echoes, control flow, loops, expressions and helpers.
- [Layouts, stacks and components](layouts-and-components.md): inheritance, stacks, anonymous and class components.
- [Cookbook](cookbook.md): complete recipes for forms, pagination, mail, components, custom directives and policies.
- [Extending oxblade](extending.md): custom directives, component prefixes, replay recipes, shared budgets and regions.
