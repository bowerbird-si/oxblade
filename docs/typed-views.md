# Typed views and checking

Derive `Shape` and `View` on Rust view models and run `blade:check` in CI to catch template errors before deploy.

Instead of passing untyped JSON maps into templates and discovering typos at render time, link a Rust struct to a Blade template with `#[derive(Serialize, oxblade::Shape, oxblade::View)]`. The static checker inspects your templates against those view models, creators, composers, shared data and registered extensions.

## Link a Rust struct to a template

Add `serde::Serialize`, `oxblade::Shape` and `oxblade::View` to a struct and point `#[view("...")]` at its template name:

```rust
use serde::Serialize;

#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("books.index")]
struct BooksPage {
    heading: String,
    titles: Vec<String>,
}
```

`oxblade::View` requires both `Shape` and `Serialize` and does not derive them automatically. Each `#[view("...")]` attribute takes one nonempty view name and sets `View::NAME`. For concrete types that the linker retains, the derive also emits a checker registration so `blade:check` knows which model renders that template.

Render a typed model in two ways:

- **Standalone (`oxblade`):** call `env.render_model(&model)` to serialize `model` and render `T::NAME`, or `oxblade::view(model)` to get a `ViewModel<T>` wrapper.
- **Laravel for Rust (`oxblade-laravel`):** call `oxblade_laravel::view(model)` to get `laravel::Result<laravel::view::View>`, preserving trusted `oxblade::Html` values inside the model.

### Attach extra fields with `prepare_view`

When a handler builds a typed view and needs to attach one or two extra values before returning the `View`, use `oxblade_laravel::prepare_view(model)`:

```rust
use laravel::view::View;
use oxblade_laravel::prepare_view;

fn show_books(page: BooksPage, notice: &str) -> laravel::Result<View> {
    prepare_view(page)?
        .with("notice", notice)?
        .build()
}
```

`prepare_view` keeps the typed HTML provenance carried by `model` while validating extra `.with(name, value)` additions before `.build()`.

## Describe shapes with `#[derive(Shape)]`

`Shape` describes the directional Serde representation of a Rust type so the checker knows every field name, optionality and variant shape a template can read (or a class component can deserialize).

`#[derive(oxblade::Shape)]` understands the standard Serde container, variant and field attributes supported at each site, including:

- `#[serde(rename = "...")]` and `#[serde(rename_all = "...")]`
- `#[serde(skip)]`, `#[serde(skip_serializing)]`, `#[serde(skip_deserializing)]`
- `#[serde(default)]` and `#[serde(default = "...")]`
- `#[serde(flatten)]` and `#[serde(alias = "...")]`
- Enum tagging (`tag`, `content`, `untagged`)

Three oxblade-specific field attributes handle types whose runtime representation differs from their Rust structure:

- **`#[shape(as = Type)]`:** describes a different wire representation when a field uses a custom `Serialize` / `Deserialize` implementation or a third-party type that does not derive `Shape`.
- **`#[shape(display = "name")]`:** tells the checker that the field uses a named `stringable` formatter registered on the environment or `BladeEngine`.
- **`#[inject]`:** marks an injected service field on a class component so it is excluded from prop shapes and Serde deserialization.

### Register shared data shapes

View models cover per-view data. To tell the checker about data injected into every view (such as shared navigation or tenant settings), derive `oxblade::Shared` on the struct whose fields match what your application shares:

```rust
use serde::Serialize;

#[derive(Serialize, oxblade::Shape, oxblade::Shared)]
struct SharedLayout {
    site_name: String,
    support_url: String,
}
```

`#[derive(oxblade::Shared)]` registers the **shape** for static checking. Supply the live runtime values separately through your application's view sharing or composers.

## Run `blade:check` in development and CI

In a Laravel for Rust application that registers `BladeServiceProvider`, run the console command:

```sh
cargo run -- blade:check
```

`blade:check` exits with a failing status whenever any template has an error or a disallowed debug directive.

### Run the checker from an integration test

For a fast check inside `cargo test`, boot your test application (passing its root path to `for_testing(...)`) and run the registered `blade:check` command, or call `oxblade_laravel::check(&app)` with the engine your provider builds:

```rust
use laravel::{Application, testing::MakesConsoleRequests};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};

fn blade_engine() -> BladeEngine {
    BladeEngine::new()
}

let app = Application::configure()
    .for_testing(env!("CARGO_MANIFEST_DIR"))
    .with_providers(|providers| {
        providers.add(BladeServiceProvider::new(|_| blade_engine()));
    })
    .create();

app.command("blade:check").await.assert_successful();
oxblade_laravel::check(&app)
    .engine(&blade_engine())
    .run()?
    .assert_clean();
```

`oxblade_laravel::check(&app)` starts without an engine, so on its own it does not see the provider's routes, extensions or catalogued views. The `blade:check` command always uses the engine registered by `BladeServiceProvider`, including package registrations made at boot. `check(&app)` returns a `BladeCheck` builder with optional overrides:

- `.engine(&engine)` — use that engine's routes, extensions and `catalogue_view` sources. Package registrations apply only to the registered engine after boot, so use the command when packages extend Blade
- `.routes(&aliases)` — supply route aliases explicitly when checking outside a full router boot
- `.namespace(name, dir)` — add extra view directories to discover
- `.run()` — returns `laravel::Result<CheckResult>` with `.report`, `.sources`, `.is_clean()`, `.assert_clean()` and formatted `Display` output

For embedded Blade views that the finder cannot enumerate on disk, register their sources with `BladeEngine::catalogue_view(name, source)` so `blade:check` inspects them too.

## What `blade:check` checks

A linked `#[derive(oxblade::View)]` model gives the checker the names and types a view receives. The checker follows static includes and applies typed creators and composers after include data. It checks names, expressions, helper arguments, component props and declared slots.

A view without a model can still be checked for invalid calls and known types. Unknown data bindings on those views are reported as unchecked. Helper calls use the same `@use` aliases as rendering. In `@break` and `@continue`, a Boolean controls whether to jump and an integer sets how many enclosing loops or switches to leave. The checker validates literal depths and reports computed depths as unchecked.

### Extensions and signatures

The console command uses the same package and application registrations as the renderer. Template directives are expanded before checking. Register a callback with `helper_with_signature`, `directive_fn_with_signature`, `block_directive_fn_with_signature` or `block_directive_fn_lazy_with_signature` to check its arguments:

```rust
use oxblade::{
    check::Signature,
    engine::Environment,
    loader::MemoryLoader,
    shape::TypeDesc,
};

let env = Environment::builder(MemoryLoader::new())
    .directive_fn_with_signature(
        "badge_label",
        |args, out, _| out.escaped(args.string(0)?),
        Signature::new(vec![TypeDesc::String], TypeDesc::Null),
    )?
    .build();
```

A directive writes its own output, so the checker uses only its parameter types.

### Components and exposed methods

Static component names, including string literals on `<x-dynamic-component>`, use the renderer's lookup order: aliases and exact classes win, then the longest prefix with a hyphen and a nonempty suffix, then anonymous views. A prefix callback decides which props and slots it accepts and which view it renders.

For a registered `#[oxblade::component]` with a default view, the checker uses its projected props and exposed method names and argument counts. That scope follows ordinary includes even when a partial declares `@props`. A page that includes the same file without the component does not get its methods. A missing default view is an error at the component tag when the checker can enumerate its sources; if it cannot, the call reports an unchecked source lookup.

Computed component names and custom output hooks are unchecked at the component call. For registrations without checker metadata, bare calls in a possible default class view are unchecked only on the class path. Unresolved migration `todo(...)` calls are always errors. Exposed method argument and result types are not inferred from Rust signatures.

### Package template-check hooks (`TemplateCheck`)

Companion packages can attach custom static template checks to `blade:check` without depending on internal AST types. Register a `TemplateCheck` callback on `EnvironmentBuilder::template_check`, `Checker::add_template_check`, `BladeEngine::template_check`, or `BladeCheck::template_check` (or inside `register_blade_extensions`):

```rust
use oxblade::check::HtmlAttributeValue;
use oxblade_laravel::BladeEngine;

let engine = BladeEngine::new().template_check(|cx| {
    for &attr in cx.html_attributes() {
        if attr.name == "wire:click"
            && matches!(attr.value, Some(HtmlAttributeValue::Literal { raw: "", .. }))
        {
            cx.error("wire.empty-action", attr.span, "wire:click requires an action")
                .note("Pass a component method name such as wire:click=\"save\".");
        }
    }
});
```

Each callback runs once per visited template after built-in checks and receives a `TemplateCheckContext` providing `view_name()`, `source_name()`, `file()`, `source()`, `html_attributes()`, and diagnostic builders (`emit`, `error`, `warn`, `unchecked`) returning a `DiagnosticHandle` for optional `.note(...)` and `.fix(...)` attachments. `html_attributes()` lazily scans statically named HTML and component attributes once per view, skipping Blade comments, `@verbatim`, `@php`, `@code`, `<script>`, and `<style>` bodies, and distinguishes `HtmlAttributeValue::Literal` from `HtmlAttributeValue::Dynamic`.

### Unchecked paths and debug directives

The check report lists paths that rely on runtime data, including computed names, untyped helper or directive signatures and operations whose result depends on values supplied at render time.

Use `app.debug = false` in the checked app configuration to fail on `@dump` and `@dd` without evaluating their operands. In debug environments (`app.debug = true`), the checker warns and checks the operands instead.

## Check standalone templates without Laravel

Outside Laravel for Rust, parse a source into a `SourceMap`, describe your `Shape` into a `TypeRegistry` and run `oxblade::check::Checker`:

```rust
use oxblade::{
    check::Checker,
    engine::Environment,
    loader::{MemoryLoader, Source},
    shape::{Direction, Shape, TypeRegistry},
    span::SourceMap,
};
use serde::Serialize;

#[derive(Serialize, oxblade::Shape)]
struct Greeting {
    name: String,
}

let env = Environment::builder(MemoryLoader::new()).build();
let mut sources = SourceMap::new();
let parsed = env.parse_source(&Source::new("greeting", "Hello, {{ name }}!"), &mut sources)?;
assert!(parsed.errors.is_empty(), "parse errors: {:?}", parsed.errors);
let mut registry = TypeRegistry::default();
let shape = Greeting::describe(&mut registry, Direction::Serialize);
let checker = Checker::new(&registry, &sources, &());
let scope = checker.scope(shape);
let report = checker.check(&parsed.template, &scope);
report.assert_clean(&sources);
```

`parse_source` returns `Ok` even when the parser recovers from a syntax error. It lists those diagnostics in `parsed.errors`, and `parsed.template` holds only the parts that parsed, so fail on `parsed.errors` before running the checker.

## Next steps

- Write custom directives, helpers and package extensions with signatures in [Extending oxblade](extending.md).
- See a complete CI test setup in the [Cookbook](cookbook.md#typed-view-models-and-a-bladecheck-ci-test).
- Troubleshoot common checker diagnostics in [Troubleshooting](troubleshooting.md).
